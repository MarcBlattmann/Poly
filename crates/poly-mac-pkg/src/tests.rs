use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use poly_crypto::HashAlg;

use crate::dmg::build_test_hfs_plus_volume;
use crate::gzip::test_codec::{deflate_stored, gzip_compress_stored, zlib_compress_stored};
use crate::*;

// ---------------------------------------------------------------------------
// Synthetic fixture builders
// ---------------------------------------------------------------------------

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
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

/// Build an `odc` (POSIX `070707`) cpio archive for `.pkg` `Payload` tests.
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

struct XarSpec {
    files: Vec<(String, Vec<u8>, u32, bool)>, // (path, raw_bytes, mode, gzip_encode)
}

impl XarSpec {
    fn new() -> Self {
        Self { files: Vec::new() }
    }

    fn add_file(mut self, path: &str, data: &[u8], mode: u32, gzip_encode: bool) -> Self {
        self.files.push((String::from(path), data.to_vec(), mode, gzip_encode));
        self
    }

    fn build(self) -> Vec<u8> {
        let mut heap = Vec::new();
        // Reserve 20 bytes at offset 0 of heap for the SHA-1 TOC checksum.
        heap.extend_from_slice(&[0u8; 20]);

        let mut toc = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xar><toc>\
             <checksum style=\"sha1\"><offset>0</offset><size>20</size></checksum>",
        );

        let mut next_id = 1u32;
        for (path, raw_data, mode, use_gzip) in &self.files {
            let parts: Vec<&str> = path.split('/').collect();
            for dir in &parts[..parts.len() - 1] {
                toc.push_str(&format!(
                    "<file id=\"{next_id}\"><name>{dir}</name><type>directory</type><mode>0755</mode>"
                ));
                next_id += 1;
            }
            let file_name = parts.last().unwrap();
            let archived = if *use_gzip { gzip_compress_stored(raw_data) } else { raw_data.clone() };
            let enc = if *use_gzip { "application/x-gzip" } else { "application/octet-stream" };
            let offset = heap.len();
            let length = archived.len();
            let size = raw_data.len();
            let arch_sha = hex_lower(&poly_crypto::digest(HashAlg::Sha1, &archived));
            let ext_sha = hex_lower(&poly_crypto::digest(HashAlg::Sha1, raw_data));
            heap.extend_from_slice(&archived);

            toc.push_str(&format!(
                "<file id=\"{next_id}\"><name>{file_name}</name><type>file</type><mode>{mode:04o}</mode>\
                 <data><offset>{offset}</offset><length>{length}</length><size>{size}</size>\
                 <encoding style=\"{enc}\"/>\
                 <archived-checksum style=\"sha1\">{arch_sha}</archived-checksum>\
                 <extracted-checksum style=\"sha1\">{ext_sha}</extracted-checksum>\
                 </data></file>"
            ));
            next_id += 1;
            for _ in 0..parts.len() - 1 {
                toc.push_str("</file>");
            }
        }
        toc.push_str("</toc></xar>");

        let toc_bytes = toc.as_bytes();
        let toc_z = zlib_compress_stored(toc_bytes);
        let toc_sha = poly_crypto::digest(HashAlg::Sha1, &toc_z);
        heap[..20].copy_from_slice(&toc_sha);

        let mut out = Vec::new();
        out.extend_from_slice(&XAR_MAGIC);
        out.extend_from_slice(&(XAR_MIN_HEADER_SIZE as u16).to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes()); // version
        out.extend_from_slice(&(toc_z.len() as u64).to_be_bytes());
        out.extend_from_slice(&(toc_bytes.len() as u64).to_be_bytes());
        out.extend_from_slice(&1u32.to_be_bytes()); // SHA-1
        out.extend_from_slice(&toc_z);
        out.extend_from_slice(&heap);
        out
    }
}

fn build_mish(runs: &[BlkxRun], total_sectors: u64, data_offset: u64) -> Vec<u8> {
    let mut buf = vec![0u8; dmg::MISH_HEADER_SIZE + runs.len() * dmg::MISH_RUN_SIZE];
    buf[0..4].copy_from_slice(&MISH_MAGIC);
    buf[4..8].copy_from_slice(&1u32.to_be_bytes());
    buf[8..16].copy_from_slice(&0u64.to_be_bytes());
    buf[16..24].copy_from_slice(&total_sectors.to_be_bytes());
    buf[24..32].copy_from_slice(&data_offset.to_be_bytes());
    buf[200..204].copy_from_slice(&(runs.len() as u32).to_be_bytes());
    for (i, r) in runs.iter().enumerate() {
        let off = dmg::MISH_HEADER_SIZE + i * dmg::MISH_RUN_SIZE;
        buf[off..off + 4].copy_from_slice(&r.entry_type.to_be_bytes());
        buf[off + 4..off + 8].copy_from_slice(&r.comment.to_be_bytes());
        buf[off + 8..off + 16].copy_from_slice(&r.sector_start.to_be_bytes());
        buf[off + 16..off + 24].copy_from_slice(&r.sector_count.to_be_bytes());
        buf[off + 24..off + 32].copy_from_slice(&r.comp_offset.to_be_bytes());
        buf[off + 32..off + 40].copy_from_slice(&r.comp_length.to_be_bytes());
    }
    buf
}

fn build_udif_dmg(part_name: &str, data_fork: &[u8], mish: &[u8], total_sectors: u64) -> Vec<u8> {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\
         <key>resource-fork</key><dict>\
         <key>blkx</key><array><dict>\
         <key>Name</key><string>{part_name}</string>\
         <key>ID</key><string>0</string>\
         <key>Data</key><data>{}</data>\
         </dict></array>\
         </dict></dict></plist>",
        base64_encode(mish)
    );
    let xml_bytes = xml.as_bytes();
    let xml_offset = data_fork.len() as u64;
    let xml_length = xml_bytes.len() as u64;

    let mut koly = [0u8; KOLY_SIZE];
    koly[0..4].copy_from_slice(&KOLY_MAGIC);
    koly[4..8].copy_from_slice(&4u32.to_be_bytes());
    koly[8..12].copy_from_slice(&(KOLY_SIZE as u32).to_be_bytes());
    koly[24..32].copy_from_slice(&0u64.to_be_bytes());
    koly[32..40].copy_from_slice(&(data_fork.len() as u64).to_be_bytes());
    koly[216..224].copy_from_slice(&xml_offset.to_be_bytes());
    koly[224..232].copy_from_slice(&xml_length.to_be_bytes());
    koly[492..500].copy_from_slice(&total_sectors.to_be_bytes());

    let mut out = Vec::with_capacity(data_fork.len() + xml_bytes.len() + KOLY_SIZE);
    out.extend_from_slice(data_fork);
    out.extend_from_slice(xml_bytes);
    out.extend_from_slice(&koly);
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

// ---------------------------------------------------------------------------
// Gzip & XML tests
// ---------------------------------------------------------------------------

#[test]
fn gzip_handles_extensions_and_multi_member() {
    // Build a member with FEXTRA | FNAME | FCOMMENT | FHCRC.
    let body1 = b"hello ";
    let mut g = vec![0x1f, 0x8b, 0x08, 0x1e, 0, 0, 0, 0, 0x00, 0x03];
    g.extend_from_slice(&3u16.to_le_bytes()); // FEXTRA len=3
    g.extend_from_slice(b"abc");
    g.extend_from_slice(b"payload.cpio\0"); // FNAME
    g.extend_from_slice(b"test comment\0"); // FCOMMENT
    let hcrc = (poly_png::crc32(&[&g]) & 0xffff) as u16;
    g.extend_from_slice(&hcrc.to_le_bytes());
    g.extend_from_slice(&deflate_stored(body1));
    g.extend_from_slice(&poly_png::crc32(&[body1]).to_le_bytes());
    g.extend_from_slice(&(body1.len() as u32).to_le_bytes());

    // Append second member.
    g.extend_from_slice(&gzip_compress_stored(b"world!"));

    assert_eq!(gzip::decompress(&g, 1024).unwrap(), b"hello world!");
    assert!(matches!(gzip::decompress(&g, 5), Err(Error::LimitExceeded(_))));

    // Flip CRC-32 byte of second member -> ChecksumMismatch.
    let mut bad = g.clone();
    let idx = bad.len() - 6;
    bad[idx] ^= 0xff;
    assert!(matches!(gzip::decompress(&bad, 1024), Err(Error::ChecksumMismatch(_))));
}

#[test]
fn xml_and_plist_reject_excessive_nesting() {
    let deep_xml = format!("{}{}", "<a>".repeat(xml::MAX_XML_DEPTH + 4), "</a>".repeat(xml::MAX_XML_DEPTH + 4));
    assert!(matches!(xml::parse(deep_xml.as_bytes()), Err(Error::LimitExceeded(_))));

    let deep_plist = format!(
        "<plist>{}{}</plist>",
        "<array>".repeat(xml::MAX_XML_DEPTH + 4),
        "</array>".repeat(xml::MAX_XML_DEPTH + 4)
    );
    assert!(matches!(xml::safe_parse_plist(deep_plist.as_bytes()), Err(Error::LimitExceeded(_))));
}

// ---------------------------------------------------------------------------
// XAR tests
// ---------------------------------------------------------------------------

#[test]
fn xar_roundtrip_verifies_checksums_and_nested_paths() {
    let info = b"<pkg-info identifier=\"org.poly.test\" version=\"1.2.3\" install-location=\"/Applications\"/>";
    let data = b"binary-blob-contents-0123456789";
    let archive_bytes = XarSpec::new()
        .add_file("Demo.pkg/PackageInfo", info, 0o644, false)
        .add_file("Demo.pkg/Payload", data, 0o644, true)
        .build();

    let xar = XarArchive::parse(&archive_bytes).unwrap();
    assert_eq!(xar.header().version, 1);
    assert_eq!(xar.header().cksum_alg, ChecksumAlgorithm::Sha1);
    assert!(xar.find("Demo.pkg").is_some());
    assert_eq!(xar.find("Demo.pkg").unwrap().kind, XarEntryKind::Directory);
    assert_eq!(xar.extract_path("Demo.pkg/PackageInfo", 4096).unwrap(), info);
    assert_eq!(xar.extract_path("Demo.pkg/Payload", 4096).unwrap(), data);
    assert!(matches!(xar.extract_path("missing", 4096), Err(Error::NotFound(_))));

    // Tamper with a payload byte -> ChecksumMismatch.
    let mut tampered = archive_bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    let xar_bad = XarArchive::parse(&tampered).unwrap();
    assert!(matches!(xar_bad.extract_path("Demo.pkg/Payload", 4096), Err(Error::ChecksumMismatch(_))));
}

#[test]
fn xar_rejects_bzip2_cleanly() {
    let toc = b"<xar><toc><file id=\"1\"><name>Payload</name><type>file</type><data>\
                <offset>0</offset><length>4</length><size>4</size>\
                <encoding style=\"application/x-bzip2\"/></data></file></toc></xar>";
    let toc_z = zlib_compress_stored(toc);
    let mut raw = Vec::new();
    raw.extend_from_slice(&XAR_MAGIC);
    raw.extend_from_slice(&(XAR_MIN_HEADER_SIZE as u16).to_be_bytes());
    raw.extend_from_slice(&1u16.to_be_bytes());
    raw.extend_from_slice(&(toc_z.len() as u64).to_be_bytes());
    raw.extend_from_slice(&(toc.len() as u64).to_be_bytes());
    raw.extend_from_slice(&0u32.to_be_bytes());
    raw.extend_from_slice(&toc_z);
    raw.extend_from_slice(b"BZh9");

    let xar = XarArchive::parse(&raw).unwrap();
    assert!(matches!(xar.extract_path("Payload", 1024), Err(Error::UnsupportedFormat(_))));
}

// ---------------------------------------------------------------------------
// .pkg inspection, install & uninstall tests
// ---------------------------------------------------------------------------

#[test]
fn pkg_component_odc_install_and_clean_uninstall() {
    let plist = sample_info_plist("org.poly.notes", "Notes", "Poly Notes", "2.4.0", "NotesBin", "NotesIcon");
    let exe_bytes = b"\xcf\xfa\xed\xfeMACH-O-STUB";
    let icon_bytes = b"icns-fake-icon";
    let cpio = build_odc_cpio(&[
        (".", 0o040755, b""),
        ("./Notes.app", 0o040755, b""),
        ("./Notes.app/Contents", 0o040755, b""),
        ("./Notes.app/Contents/Info.plist", 0o100644, &plist),
        ("./Notes.app/Contents/MacOS", 0o040755, b""),
        ("./Notes.app/Contents/MacOS/NotesBin", 0o100755, exe_bytes),
        ("./Notes.app/Contents/Resources", 0o040755, b""),
        ("./Notes.app/Contents/Resources/NotesIcon.icns", 0o100644, icon_bytes),
        ("./Notes.app/Contents/Current", 0o120777, b"MacOS/NotesBin"),
    ]);
    let pkg_info = b"<pkg-info identifier=\"org.poly.notes.pkg\" version=\"2.4.0\" \
                     install-location=\"/Applications\" numberOfFiles=\"9\" installKBytes=\"4\"/>";
    let pkg_bytes =
        XarSpec::new().add_file("PackageInfo", pkg_info, 0o644, false).add_file("Payload", &cpio, 0o644, true).build();

    let mut fs = MemoryFs::new();
    let cfg = InstallConfig::default();
    let res = install_pkg(&mut fs, &pkg_bytes, &cfg).unwrap();

    assert_eq!(res.plan.package_id, "org.poly.notes.pkg");
    assert_eq!(res.plan.version, "2.4.0");
    assert_eq!(res.plan.apps.len(), 1);
    assert_eq!(res.plan.apps[0].label(), "Poly Notes");
    assert_eq!(res.plan.launchers.len(), 1);
    assert_eq!(res.plan.launchers[0].exec_path.as_deref(), Some("/Applications/Notes.app/Contents/MacOS/NotesBin"));
    assert_eq!(
        res.plan.launchers[0].icon_path.as_deref(),
        Some("/Applications/Notes.app/Contents/Resources/NotesIcon.icns")
    );

    assert_eq!(fs.read_file("/Applications/Notes.app/Contents/MacOS/NotesBin").unwrap(), exe_bytes);
    assert_eq!(fs.file_mode("/Applications/Notes.app/Contents/MacOS/NotesBin"), Some(0o755));
    assert_eq!(fs.symlink_target("/Applications/Notes.app/Contents/Current"), Some("MacOS/NotesBin"));
    assert!(fs.exists("/Applications/.poly-launchers/org.poly.notes.launcher"));
    assert!(fs.exists("/Library/Receipts/poly/org.poly.notes.pkg.receipt"));

    // Verify receipt round-trip parsing.
    let receipt_raw = String::from_utf8(fs.read_file(&res.receipt.receipt_path).unwrap()).unwrap();
    assert_eq!(Receipt::from_text(&receipt_raw).unwrap(), res.receipt);

    // Uninstall cleanly by ID.
    let report = uninstall_by_id(&mut fs, "org.poly.notes.pkg", DEFAULT_RECEIPTS_DIR).unwrap();
    assert_eq!(report.removed_files, 3);
    assert_eq!(report.removed_symlinks, 1);
    assert_eq!(report.removed_launchers, 1);
    assert!(report.receipt_removed);
    assert!(!fs.exists("/Applications/Notes.app/Contents/MacOS/NotesBin"));
    assert!(!fs.exists("/Applications/Notes.app/Contents/Current"));
    assert!(!fs.exists("/Applications/Notes.app"));
    assert!(!fs.exists("/Library/Receipts/poly/org.poly.notes.pkg.receipt"));
}

#[test]
fn pkg_product_archive_with_distribution_and_newc_cpio() {
    let plist = sample_info_plist("org.poly.synth", "Synth", "Poly Synth", "1.0.1", "SynthApp", "synth.icns");
    let mut w = poly_cpio::Writer::new(poly_cpio::Format::Newc);
    w.dir(b"./Synth.app", 0o755);
    w.dir(b"./Synth.app/Contents", 0o755);
    w.file(b"./Synth.app/Contents/Info.plist", 0o644, &plist);
    w.dir(b"./Synth.app/Contents/MacOS", 0o755);
    w.file(b"./Synth.app/Contents/MacOS/SynthApp", 0o755, b"synth-bin");
    let cpio_newc = w.finish();

    let dist = b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\
                 <installer-gui-script minSpecVersion=\"1\">\
                 <title>Poly Synth Suite</title>\
                 <pkg-ref id=\"org.poly.synth.pkg\" version=\"1.0.1\" auth=\"none\"/>\
                 <pkg-ref id=\"org.poly.synth.pkg\">#Synth.pkg</pkg-ref>\
                 </installer-gui-script>";
    let pkg_info =
        b"<pkg-info identifier=\"org.poly.synth.pkg\" version=\"1.0.1\" install-location=\"/Applications\"/>";

    let pkg_bytes = XarSpec::new()
        .add_file("Distribution", dist, 0o644, false)
        .add_file("Synth.pkg/PackageInfo", pkg_info, 0o644, false)
        .add_file("Synth.pkg/Payload", &cpio_newc, 0o644, true)
        .build();

    let parsed = PkgPackage::parse(&pkg_bytes).unwrap();
    let d = parsed.distribution.as_ref().unwrap();
    assert_eq!(d.title.as_deref(), Some("Poly Synth Suite"));
    assert_eq!(d.pkg_refs.len(), 1);
    assert_eq!(d.pkg_refs[0].path.as_deref(), Some("Synth.pkg"));
    assert_eq!(d.pkg_refs[0].version.as_deref(), Some("1.0.1"));

    let plan = parsed.build_install_plan("/Applications").unwrap();
    assert_eq!(plan.title, "Poly Synth Suite");
    assert_eq!(plan.launchers[0].icon_path.as_deref(), Some("/Applications/Synth.app/Contents/Resources/synth.icns"));
}

#[test]
fn pkg_pbzx_raw_chunk_payload_decodes() {
    let cpio = build_odc_cpio(&[("Hello.txt", 0o100644, b"from-pbzx")]);
    let mut pbzx = Vec::new();
    pbzx.extend_from_slice(&PBZX_MAGIC);
    pbzx.extend_from_slice(&0x0100_0000u64.to_be_bytes());
    pbzx.extend_from_slice(&0x0000_0000u64.to_be_bytes()); // single raw chunk
    pbzx.extend_from_slice(&(cpio.len() as u64).to_be_bytes());
    pbzx.extend_from_slice(&cpio);

    let decoded = decode_payload(&pbzx, &Limits::default()).unwrap();
    let entries = parse_cpio(&decoded, &Limits::default()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, "Hello.txt");
    assert_eq!(entries[0].data, b"from-pbzx");
}

#[test]
fn cpio_rejects_path_traversal() {
    let evil = build_odc_cpio(&[("../escape.sh", 0o100755, b"rm -rf /")]);
    assert!(matches!(parse_cpio(&evil, &Limits::default()), Err(Error::PathTraversal(_))));
}

// ---------------------------------------------------------------------------
// UDIF .dmg & HFS+ tests
// ---------------------------------------------------------------------------

#[test]
fn dmg_reconstructs_raw_zero_and_zlib_sectors() {
    let sector0 = vec![0xAAu8; SECTOR_SIZE];
    let sector2 = vec![0xCCu8; SECTOR_SIZE * 2];
    let sector2_z = zlib_compress_stored(&sector2);

    let mut data_fork = Vec::new();
    let off0 = data_fork.len() as u64;
    data_fork.extend_from_slice(&sector0);
    let off2 = data_fork.len() as u64;
    data_fork.extend_from_slice(&sector2_z);

    let runs = vec![
        BlkxRun {
            entry_type: BLKX_COMMENT,
            comment: 0,
            sector_start: 0,
            sector_count: 0,
            comp_offset: 0,
            comp_length: 0,
        },
        BlkxRun {
            entry_type: BLKX_RAW,
            comment: 0,
            sector_start: 0,
            sector_count: 1,
            comp_offset: off0,
            comp_length: sector0.len() as u64,
        },
        BlkxRun { entry_type: BLKX_ZERO, comment: 0, sector_start: 1, sector_count: 1, comp_offset: 0, comp_length: 0 },
        BlkxRun {
            entry_type: BLKX_ZLIB,
            comment: 0,
            sector_start: 2,
            sector_count: 2,
            comp_offset: off2,
            comp_length: sector2_z.len() as u64,
        },
        BlkxRun { entry_type: BLKX_END, comment: 0, sector_start: 4, sector_count: 0, comp_offset: 0, comp_length: 0 },
    ];
    let mish = build_mish(&runs, 4, 0);
    let dmg_bytes = build_udif_dmg("disk image (Apple_HFS : 0)", &data_fork, &mish, 4);

    let dmg = DmgArchive::parse(&dmg_bytes).unwrap();
    assert_eq!(dmg.trailer.sector_count, 4);
    assert_eq!(dmg.partitions.len(), 1);
    let reader = dmg.partition_reader(0).unwrap();

    let all = reader.read_all(1024 * 1024).unwrap();
    assert_eq!(all.len(), 4 * SECTOR_SIZE);
    assert!(all[..SECTOR_SIZE].iter().all(|&b| b == 0xAA));
    assert!(all[SECTOR_SIZE..2 * SECTOR_SIZE].iter().all(|&b| b == 0x00));
    assert!(all[2 * SECTOR_SIZE..].iter().all(|&b| b == 0xCC));

    // Partial slice across zero + zlib boundary.
    let sub = reader.read_sectors(1, 2, 1024 * 1024).unwrap();
    assert!(sub[..SECTOR_SIZE].iter().all(|&b| b == 0x00));
    assert!(sub[SECTOR_SIZE..].iter().all(|&b| b == 0xCC));
}

#[test]
fn dmg_hfs_plus_end_to_end_install_and_uninstall() {
    let plist = sample_info_plist("org.poly.spark", "Spark", "Spark Editor", "3.1.0", "Spark", "AppIcon");
    let bin = b"\xcf\xfa\xed\xfeSPARK-EXEC";
    let icon = b"ICNS-DATA";
    let vol_entries = vec![
        PayloadEntry {
            path: String::from("Spark.app/Contents/Info.plist"),
            kind: PayloadKind::File,
            mode: 0o100644,
            data: plist,
            symlink_target: None,
        },
        PayloadEntry {
            path: String::from("Spark.app/Contents/MacOS/Spark"),
            kind: PayloadKind::File,
            mode: 0o100755,
            data: bin.to_vec(),
            symlink_target: None,
        },
        PayloadEntry {
            path: String::from("Spark.app/Contents/Resources/AppIcon.icns"),
            kind: PayloadKind::File,
            mode: 0o100644,
            data: icon.to_vec(),
            symlink_target: None,
        },
        PayloadEntry {
            path: String::from("Spark.app/Contents/Latest"),
            kind: PayloadKind::Symlink,
            mode: 0o120777,
            data: Vec::new(),
            symlink_target: Some(String::from("MacOS/Spark")),
        },
    ];

    let hfs_vol = build_test_hfs_plus_volume(&vol_entries);
    assert!(is_hfs_plus(&hfs_vol));
    assert_eq!(hfs_vol.len() % SECTOR_SIZE, 0);
    let total_sectors = (hfs_vol.len() / SECTOR_SIZE) as u64;

    // Compress the HFS+ volume with zlib inside UDIF.
    let z = zlib_compress_stored(&hfs_vol);
    let runs = vec![
        BlkxRun {
            entry_type: BLKX_ZLIB,
            comment: 0,
            sector_start: 0,
            sector_count: total_sectors,
            comp_offset: 0,
            comp_length: z.len() as u64,
        },
        BlkxRun {
            entry_type: BLKX_END,
            comment: 0,
            sector_start: total_sectors,
            sector_count: 0,
            comp_offset: 0,
            comp_length: 0,
        },
    ];
    let mish = build_mish(&runs, total_sectors, 0);
    let dmg_bytes = build_udif_dmg("Spark (Apple_HFS : 1)", &z, &mish, total_sectors);

    let mut fs = MemoryFs::new();
    let cfg = InstallConfig::default();
    let res = install_dmg(&mut fs, &dmg_bytes, &cfg).unwrap();

    assert_eq!(res.plan.package_id, "org.poly.spark");
    assert_eq!(res.plan.version, "3.1.0");
    assert_eq!(res.plan.title, "Spark Editor");
    assert_eq!(fs.read_file("/Applications/Spark.app/Contents/MacOS/Spark").unwrap(), bin);
    assert_eq!(fs.file_mode("/Applications/Spark.app/Contents/MacOS/Spark"), Some(0o755));
    assert_eq!(fs.symlink_target("/Applications/Spark.app/Contents/Latest"), Some("MacOS/Spark"));
    assert!(fs.exists("/Applications/.poly-launchers/org.poly.spark.launcher"));

    let report = uninstall(&mut fs, &res.receipt).unwrap();
    assert_eq!(report.removed_files, 3);
    assert_eq!(report.removed_symlinks, 1);
    assert_eq!(report.removed_launchers, 1);
    assert!(report.receipt_removed);
    assert!(!fs.exists("/Applications/Spark.app"));
}

#[test]
fn dmg_reports_bzip2_as_unsupported() {
    let runs = vec![
        BlkxRun {
            entry_type: BLKX_BZIP2,
            comment: 0,
            sector_start: 0,
            sector_count: 1,
            comp_offset: 0,
            comp_length: 4,
        },
        BlkxRun { entry_type: BLKX_END, comment: 0, sector_start: 1, sector_count: 0, comp_offset: 0, comp_length: 0 },
    ];
    let mish = build_mish(&runs, 1, 0);
    let dmg_bytes = build_udif_dmg("Apple_HFS", b"BZh9", &mish, 1);
    let dmg = DmgArchive::parse(&dmg_bytes).unwrap();
    let reader = dmg.partition_reader(0).unwrap();
    assert!(matches!(reader.read_all(4096), Err(Error::UnsupportedFormat(_))));
}

// ---------------------------------------------------------------------------
// Corrupt-input fuzz safety (zero panics)
// ---------------------------------------------------------------------------

#[test]
fn corrupt_and_truncated_inputs_never_panic() {
    let pkg_info = b"<pkg-info identifier=\"org.poly.fuzz\" version=\"0.1\" install-location=\"/Applications\"/>";
    let cpio = build_odc_cpio(&[(
        "App.app/Contents/Info.plist",
        0o100644,
        &sample_info_plist("org.poly.fuzz", "Fuzz", "Fuzz", "0.1", "Fuzz", "icon"),
    )]);
    let valid_pkg =
        XarSpec::new().add_file("PackageInfo", pkg_info, 0o644, false).add_file("Payload", &cpio, 0o644, true).build();

    // Every single truncation prefix must return Err cleanly, never panic.
    for len in 0..valid_pkg.len() {
        let _ = XarArchive::parse(&valid_pkg[..len]);
        let _ = PkgPackage::parse(&valid_pkg[..len]);
    }

    let valid_dmg = {
        let vol = vec![0u8; SECTOR_SIZE * 4];
        let z = zlib_compress_stored(&vol);
        let runs = vec![
            BlkxRun {
                entry_type: BLKX_ZLIB,
                comment: 0,
                sector_start: 0,
                sector_count: 4,
                comp_offset: 0,
                comp_length: z.len() as u64,
            },
            BlkxRun {
                entry_type: BLKX_END,
                comment: 0,
                sector_start: 4,
                sector_count: 0,
                comp_offset: 0,
                comp_length: 0,
            },
        ];
        build_udif_dmg("Apple_HFS", &z, &build_mish(&runs, 4, 0), 4)
    };
    for len in (0..valid_dmg.len()).step_by(7) {
        let _ = DmgArchive::parse(&valid_dmg[..len]);
    }

    // Deterministic xorshift PRNG fuzzing across all entry points.
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next_byte = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed & 0xff) as u8
    };
    let limits = Limits { max_toc_bytes: 8192, max_xml_bytes: 8192, max_payload_bytes: 8192, max_entries: 64 };
    for round in 0..128 {
        let len = (round * 19) % 1024;
        let buf: Vec<u8> = (0..len).map(|_| next_byte()).collect();
        let _ = XarArchive::parse_with_limits(&buf, &limits);
        let _ = PkgPackage::parse_with_limits(&buf, &limits);
        let _ = DmgArchive::parse_with_limits(&buf, &limits);
        let _ = decode_payload(&buf, &limits);
        let _ = parse_cpio(&buf, &limits);
        let _ = read_hfs_plus_entries(&buf, &limits);
        let _ = xml::parse(&buf);
        let _ = xml::safe_parse_plist(&buf);
    }

    // Targeted header bit flips on valid archives.
    for idx in 0..valid_pkg.len().min(64) {
        let mut mutated = valid_pkg.clone();
        mutated[idx] ^= 0xa5;
        let _ = PkgPackage::parse_with_limits(&mutated, &limits);
    }
    for back in 1..=KOLY_SIZE.min(valid_dmg.len()) {
        let mut mutated = valid_dmg.clone();
        let idx = mutated.len() - back;
        mutated[idx] ^= 0x5a;
        let _ = DmgArchive::parse_with_limits(&mutated, &limits);
    }
}

#[test]
fn inspect_macho_arch_distinguishes_x86_64_arm64_and_universal() {
    // Thin x86_64 Mach-O (`MH_MAGIC_64` LE, `CPU_TYPE_X86_64` = 0x01000007).
    let x86 = [0xCF, 0xFA, 0xED, 0xFE, 0x07, 0x00, 0x00, 0x01];
    assert_eq!(inspect_macho_arch(&x86), MacArch::X86_64);
    assert!(inspect_macho_arch(&x86).supports_x86_64());

    // Thin arm64 Mach-O (`MH_MAGIC_64` LE, `CPU_TYPE_ARM64` = 0x0100000C).
    let arm64 = [0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01];
    assert_eq!(inspect_macho_arch(&arm64), MacArch::Arm64Only);
    assert!(!inspect_macho_arch(&arm64).supports_x86_64());

    // Universal Fat32 with both arm64 + x86_64 slices.
    let mut universal = Vec::new();
    universal.extend_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]);
    universal.extend_from_slice(&2u32.to_be_bytes());
    universal.extend_from_slice(&0x0100_000Cu32.to_be_bytes());
    universal.extend_from_slice(&[0u8; 16]);
    universal.extend_from_slice(&0x0100_0007u32.to_be_bytes());
    universal.extend_from_slice(&[0u8; 16]);
    assert_eq!(inspect_macho_arch(&universal), MacArch::Universal);
    assert!(inspect_macho_arch(&universal).supports_x86_64());

    // Fat32 containing only arm64.
    let mut fat_arm64 = Vec::new();
    fat_arm64.extend_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]);
    fat_arm64.extend_from_slice(&1u32.to_be_bytes());
    fat_arm64.extend_from_slice(&0x0100_000Cu32.to_be_bytes());
    fat_arm64.extend_from_slice(&[0u8; 16]);
    assert_eq!(inspect_macho_arch(&fat_arm64), MacArch::Arm64Only);

    // Non-Mach-O and truncated buffers never panic.
    assert_eq!(inspect_macho_arch(b""), MacArch::Unknown);
    assert_eq!(inspect_macho_arch(b"#!/bin/sh\n"), MacArch::Unknown);
    assert_eq!(inspect_macho_arch(&[0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x41]), MacArch::Unknown);
}
