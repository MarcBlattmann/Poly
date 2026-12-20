//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-pkg`.
//!
//! Exercises `.deb`, `.rpm`, `.flatpak`/`.flatpakref`/`.flatpakrepo`, `ar`,
//! `tar`, CAB, CFB (OLE2 compound file), MSI (including Billion Laughs
//! template expansion), and PE icon/DIB-to-PNG parsers against truncated,
//! OOM-bomb, cyclic FAT, and mutated inputs.

use poly_pkg::{
    ar, deb, flatpak, format, rpm, tar,
    windows::{cab, cfb, msi, program},
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { (self.next() as usize) % bound }
    }
}

fn slice_reader(data: &[u8]) -> impl FnMut(u64, &mut [u8]) -> usize + '_ {
    move |at, buf| {
        let Ok(at) = usize::try_from(at) else { return 0 };
        if at >= data.len() {
            return 0;
        }
        let n = (data.len() - at).min(buf.len());
        buf[..n].copy_from_slice(&data[at..at + n]);
        n
    }
}

fn exercise_pkg(data: &[u8]) {
    let _ = format::detect(data);
    let _ = ar::members(data);
    let _ = tar::files(data);
    let _ = deb::read_info(data);
    let _ = rpm::read_info(data);
    let _ = flatpak::inspect(data);

    if let Ok(c) = cab::Cabinet::parse(data) {
        let _ = c.extract_all();
    }
    {
        let mut r = slice_reader(data);
        let _ = cfb::Cfb::open(&mut r);
    }
    {
        let mut r = slice_reader(data);
        let _ = msi::MsiDatabase::open(&mut r);
    }
    let _ = msi::parse_summary_info(data);
    let _ = msi::icon_bytes_to_png(data, 0);
    {
        let mut r = slice_reader(data);
        if let Ok(mut img) = program::Image::open(&mut r) {
            let _ = img.icon(0);
        }
    }
}

#[test]
fn adversarial_edge_cases_and_oom_bombs() {
    exercise_pkg(&[]);
    exercise_pkg(&[0xff; 1024]);
    exercise_pkg(&[0x00; 1024]);

    // 1. deb::human_kib(u64::MAX) previously overflowed `kib * 1024` in debug builds.
    let s = deb::human_kib(u64::MAX);
    assert!(!s.is_empty());

    // 2. Zero-dimension icon/DIB must never divide by zero or panic.
    assert!(msi::icon_bytes_to_png(&[0u8; 64], 0).is_none());

    // 3. Crafted CFB header claiming u32::MAX directory/FAT sectors (must fail cleanly).
    let mut cfb_bomb = vec![0u8; 512];
    cfb_bomb[0..8].copy_from_slice(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    cfb_bomb[0x1e..0x20].copy_from_slice(&9u16.to_le_bytes()); // sector shift = 9 (512B)
    cfb_bomb[0x2c..0x30].copy_from_slice(&u32::MAX.to_le_bytes()); // num FAT sectors
    cfb_bomb[0x30..0x34].copy_from_slice(&0u32.to_le_bytes()); // first dir sector
    exercise_pkg(&cfb_bomb);

    // 4. Crafted CAB header claiming huge folder/file counts.
    let mut cab_bomb = vec![0u8; 64];
    cab_bomb[0..4].copy_from_slice(b"MSCF");
    cab_bomb[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    cab_bomb[26..28].copy_from_slice(&u16::MAX.to_le_bytes());
    cab_bomb[28..30].copy_from_slice(&u16::MAX.to_le_bytes());
    exercise_pkg(&cab_bomb);

    // 5. Crafted RPM lead + header claiming u32::MAX index entries / data store size.
    let mut rpm_bomb = vec![0u8; 128];
    rpm_bomb[0..4].copy_from_slice(&rpm::LEAD_MAGIC);
    rpm_bomb[4] = 3; // RPM v3
    rpm_bomb[96..100].copy_from_slice(&rpm::HEADER_MAGIC);
    rpm_bomb[104..108].copy_from_slice(&u32::MAX.to_le_bytes());
    rpm_bomb[108..112].copy_from_slice(&u32::MAX.to_le_bytes());
    exercise_pkg(&rpm_bomb);
}

#[test]
fn deterministic_prng_pkg_fuzz() {
    let mut rng = Rng::new(0x504b_475f_4655_5a5a);

    // Build valid .deb and .rpm seeds using the crate's own builders and mutate them.
    let deb_seed = deb::build(
        &[("control", b"Package: demo\nVersion: 1.0\nArchitecture: amd64\nDescription: hi\n")],
        &[("usr/bin/demo", b"hello")],
    );
    assert!(deb::read_info(&deb_seed).is_ok());

    let rpm_seed = rpm::build(
        3,
        "demo-1.0-1",
        &[],
        &[
            (rpm::RPMTAG_NAME, rpm::TagValue::String("demo")),
            (rpm::RPMTAG_VERSION, rpm::TagValue::String("1.0")),
            (rpm::RPMTAG_RELEASE, rpm::TagValue::String("1")),
            (rpm::RPMTAG_ARCH, rpm::TagValue::String("x86_64")),
            (rpm::RPMTAG_SUMMARY, rpm::TagValue::String("Demo package")),
            (rpm::RPMTAG_DESCRIPTION, rpm::TagValue::String("Demo description")),
            (rpm::RPMTAG_SIZE, rpm::TagValue::Int32(&[4096])),
            (rpm::RPMTAG_DIRNAMES, rpm::TagValue::StringArray(&["/usr/bin/"])),
            (rpm::RPMTAG_BASENAMES, rpm::TagValue::StringArray(&["demo"])),
            (rpm::RPMTAG_DIRINDEXES, rpm::TagValue::Int32(&[0])),
        ],
    );
    assert!(rpm::read_info(&rpm_seed).is_ok());

    for seed in [&deb_seed[..], &rpm_seed[..]] {
        // Sampled prefix truncations across the whole seed.
        let step = (seed.len() / 64).max(1);
        for len in (0..=seed.len()).step_by(step) {
            exercise_pkg(&seed[..len]);
        }
        // 150 mutated versions of each valid package.
        for _ in 0..150 {
            let mut buf = seed.to_vec();
            for _ in 0..(1 + rng.usize(16)) {
                if buf.is_empty() {
                    break;
                }
                let p = rng.usize(buf.len());
                buf[p] = (rng.next() & 0xff) as u8;
            }
            exercise_pkg(&buf);
        }
    }

    // 300 pure random blobs (some prefixed with known format magics).
    let magics: [&[u8]; 5] = [
        b"!<arch>\n",
        &[0xed, 0xab, 0xee, 0xdb],
        b"MSCF",
        &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1],
        b"[Flatpak Ref]\n",
    ];
    for i in 0..300 {
        let len = rng.usize(1024);
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        let magic = magics[i % magics.len()];
        if buf.len() >= magic.len() {
            buf[..magic.len()].copy_from_slice(magic);
        }
        exercise_pkg(&buf);
    }
}
