//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-font`.
//!
//! Exercises TrueType/OpenType/TTC parsing, `glyf` composite DAG expansion,
//! `CFF ` Type 2 charstring execution, glyph rasterization, text layout &
//! rendering (`u32::MAX` wrap/width, `-i32::MIN` origin), and fontconfig
//! pattern/config/sort handling (including `NaN`/`inf` float scores).

use poly_font::{
    Bitmap, Font, GlyphCache, GlyphId, Image, LayoutOptions, RenderMode, fc, font_count, layout, render_glyph,
    render_layout,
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

fn exercise_font(data: &[u8]) {
    let _ = font_count(data);
    for parsed in [Font::parse(data), Font::parse_index(data, 0), Font::parse_index(data, 1)] {
        let Ok(font) = parsed else { continue };
        let _ = font.vmetrics();
        let _ = font.style();
        let _ = font.gdi_metrics();
        let _ = font.family_name();
        let _ = font.num_glyphs();
        for ch in ['A', ' ', '\u{1f600}', '\0'] {
            if let Some(gid) = font.glyph_index(ch) {
                let _ = font.hmetrics(gid);
                let _ = font.outline(gid);
                let _ = render_glyph(&font, gid, 16.0, 0.0, RenderMode::Gray);
            }
        }
        // Probe extreme glyph IDs and kerning pairs.
        let _ = font.outline(GlyphId(0));
        let _ = font.outline(GlyphId(u16::MAX));
        let _ = font.kerning(GlyphId(0), GlyphId(1));
        let _ = font.kerning(GlyphId(u16::MAX), GlyphId(u16::MAX));
        let opts = LayoutOptions::new(16.0);
        let lay = layout(&font, "Hello World\n1234", &opts);
        let mut cache = GlyphCache::new(64 * 1024);
        let _ = render_layout(&font, 1, &mut cache, &lay, RenderMode::Gray);
    }
}

#[test]
fn fc_sort_handles_nan_and_inf_without_panicking() {
    let mut set = fc::FontSet::new();
    for (i, px) in [12.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 16.0].into_iter().enumerate() {
        let mut p = fc::Pattern::new();
        p.add("family", fc::Value::Str(format!("Font{i}")));
        p.add("pixelsize", fc::Value::Double(px));
        set.add(p);
    }
    let mut query = fc::Pattern::parse("Font0").unwrap();
    query.add("pixelsize", fc::Value::Double(f64::INFINITY));
    let cfg = fc::Config::default();
    let sorted = set.sort(&cfg, &query);
    assert_eq!(sorted.len(), 5);
}

#[test]
fn image_draw_and_layout_extreme_coordinates_do_not_panic() {
    // Regression for `-i32::MIN` negation overflow in Image::draw.
    let mut img = Image::new(8, 8, RenderMode::Gray);
    let bmp = Bitmap { width: 2, height: 2, left: 0, top: 0, mode: RenderMode::Gray, data: vec![255, 128, 64, 32] };
    img.draw(&bmp, i32::MIN, i32::MIN);
    img.draw(&bmp, i32::MAX, i32::MAX);

    let _ = fc::Pattern::parse(":pixelsize=999999999999999999999999999999999");
    let _ = fc::Config::parse("<fontconfig><alias><family>a</family></alias></fontconfig>");
}

#[test]
fn deterministic_prng_font_and_fc_fuzz() {
    let mut rng = Rng::new(0x464f_4e54_5f46_555a);
    exercise_font(&[]);
    exercise_font(&[0, 1, 0, 0, 0xff, 0xff, 0xff, 0xff]); // sfnt with 65535 tables
    exercise_font(b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff"); // TTC with u32::MAX fonts

    for i in 0..500 {
        let len = rng.usize(1024);
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        // Seed valid SFNT / OTTO / TTC headers on half of iterations to reach table parsers.
        if buf.len() >= 12 {
            match i % 4 {
                0 => buf[0..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]),
                1 => buf[0..4].copy_from_slice(b"OTTO"),
                2 => buf[0..4].copy_from_slice(b"ttcf"),
                _ => {}
            }
        }
        exercise_font(&buf);

        // Fuzz fontconfig pattern & XML config parsers.
        if !buf.is_empty() {
            let ascii: String = buf.iter().take(256).map(|&b| (0x20 + (b % 95)) as char).collect();
            let _ = fc::Pattern::parse(&ascii);
            let _ = fc::Config::parse(&ascii);
        }
    }
}
