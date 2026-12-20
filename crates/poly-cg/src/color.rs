//! Colour spaces, colours, colour conversions, and Porter-Duff / PDF blend
//! modes (`<CoreGraphics/CGColorSpace.h>`, `<CoreGraphics/CGColor.h>`,
//! `<CoreGraphics/CGContext.h>`).

use poly_libm::pow;

/// `CGColorSpaceModel`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpaceModel {
    Unknown = -1,
    Monochrome = 0,
    Rgb = 1,
    Cmyk = 2,
    Lab = 3,
    DeviceN = 4,
    Indexed = 5,
    Pattern = 6,
    Xyz = 7,
}

/// Built-in named and device colour spaces supported by `poly-cg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSpaceKind {
    DeviceGray,
    DeviceRgb,
    DeviceCmyk,
    SRgb,
    DisplayP3,
    GenericRgb,
    GenericRgbLinear,
    ExtendedSRgb,
    LinearSRgb,
    ExtendedLinearSRgb,
    ExtendedLinearItur2020,
    Itur2100Pq,
    Itur2100Hlg,
    AdobeRgb1998,
    GenericGray,
    GenericGrayGamma2_2,
    GenericCmyk,
}

impl ColorSpaceKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "kCGColorSpaceDeviceGray" => Some(Self::DeviceGray),
            "kCGColorSpaceDeviceRGB" => Some(Self::DeviceRgb),
            "kCGColorSpaceDeviceCMYK" => Some(Self::DeviceCmyk),
            "kCGColorSpaceSRGB" => Some(Self::SRgb),
            "kCGColorSpaceDisplayP3" => Some(Self::DisplayP3),
            "kCGColorSpaceGenericRGB" => Some(Self::GenericRgb),
            "kCGColorSpaceGenericRGBLinear" => Some(Self::GenericRgbLinear),
            "kCGColorSpaceExtendedSRGB" => Some(Self::ExtendedSRgb),
            "kCGColorSpaceLinearSRGB" => Some(Self::LinearSRgb),
            "kCGColorSpaceExtendedLinearSRGB" => Some(Self::ExtendedLinearSRgb),
            "kCGColorSpaceExtendedLinearITUR_2020" => Some(Self::ExtendedLinearItur2020),
            "kCGColorSpaceITUR_2100_PQ" => Some(Self::Itur2100Pq),
            "kCGColorSpaceITUR_2100_HLG" => Some(Self::Itur2100Hlg),
            "kCGColorSpaceAdobeRGB1998" => Some(Self::AdobeRgb1998),
            "kCGColorSpaceGenericGray" => Some(Self::GenericGray),
            "kCGColorSpaceGenericGrayGamma2_2" => Some(Self::GenericGrayGamma2_2),
            "kCGColorSpaceGenericCMYK" => Some(Self::GenericCmyk),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::DeviceGray => "kCGColorSpaceDeviceGray",
            Self::DeviceRgb => "kCGColorSpaceDeviceRGB",
            Self::DeviceCmyk => "kCGColorSpaceDeviceCMYK",
            Self::SRgb => "kCGColorSpaceSRGB",
            Self::DisplayP3 => "kCGColorSpaceDisplayP3",
            Self::GenericRgb => "kCGColorSpaceGenericRGB",
            Self::GenericRgbLinear => "kCGColorSpaceGenericRGBLinear",
            Self::ExtendedSRgb => "kCGColorSpaceExtendedSRGB",
            Self::LinearSRgb => "kCGColorSpaceLinearSRGB",
            Self::ExtendedLinearSRgb => "kCGColorSpaceExtendedLinearSRGB",
            Self::ExtendedLinearItur2020 => "kCGColorSpaceExtendedLinearITUR_2020",
            Self::Itur2100Pq => "kCGColorSpaceITUR_2100_PQ",
            Self::Itur2100Hlg => "kCGColorSpaceITUR_2100_HLG",
            Self::AdobeRgb1998 => "kCGColorSpaceAdobeRGB1998",
            Self::GenericGray => "kCGColorSpaceGenericGray",
            Self::GenericGrayGamma2_2 => "kCGColorSpaceGenericGrayGamma2_2",
            Self::GenericCmyk => "kCGColorSpaceGenericCMYK",
        }
    }

    pub const fn model(self) -> ColorSpaceModel {
        match self {
            Self::DeviceGray | Self::GenericGray | Self::GenericGrayGamma2_2 => ColorSpaceModel::Monochrome,
            Self::DeviceCmyk | Self::GenericCmyk => ColorSpaceModel::Cmyk,
            _ => ColorSpaceModel::Rgb,
        }
    }

    pub const fn components(self) -> usize {
        match self.model() {
            ColorSpaceModel::Monochrome => 1,
            ColorSpaceModel::Cmyk => 4,
            _ => 3,
        }
    }

    pub const fn is_wide_gamut(self) -> bool {
        matches!(
            self,
            Self::DisplayP3
                | Self::ExtendedSRgb
                | Self::ExtendedLinearSRgb
                | Self::ExtendedLinearItur2020
                | Self::Itur2100Pq
                | Self::Itur2100Hlg
                | Self::AdobeRgb1998
        )
    }

    pub const fn is_extended(self) -> bool {
        matches!(self, Self::ExtendedSRgb | Self::ExtendedLinearSRgb | Self::ExtendedLinearItur2020)
    }
}

/// `CGBlendMode` values (`<CoreGraphics/CGContext.h>`).
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    #[default]
    Normal = 0,
    Multiply = 1,
    Screen = 2,
    Overlay = 3,
    Darken = 4,
    Lighten = 5,
    ColorDodge = 6,
    ColorBurn = 7,
    SoftLight = 8,
    HardLight = 9,
    Difference = 10,
    Exclusion = 11,
    Hue = 12,
    Saturation = 13,
    Color = 14,
    Luminosity = 15,
    Clear = 16,
    Copy = 17,
    SourceIn = 18,
    SourceOut = 19,
    SourceAtop = 20,
    DestinationOver = 21,
    DestinationIn = 22,
    DestinationOut = 23,
    DestinationAtop = 24,
    Xor = 25,
    PlusDarker = 26,
    PlusLighter = 27,
}

impl BlendMode {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::Normal,
            1 => Self::Multiply,
            2 => Self::Screen,
            3 => Self::Overlay,
            4 => Self::Darken,
            5 => Self::Lighten,
            6 => Self::ColorDodge,
            7 => Self::ColorBurn,
            8 => Self::SoftLight,
            9 => Self::HardLight,
            10 => Self::Difference,
            11 => Self::Exclusion,
            12 => Self::Hue,
            13 => Self::Saturation,
            14 => Self::Color,
            15 => Self::Luminosity,
            16 => Self::Clear,
            17 => Self::Copy,
            18 => Self::SourceIn,
            19 => Self::SourceOut,
            20 => Self::SourceAtop,
            21 => Self::DestinationOver,
            22 => Self::DestinationIn,
            23 => Self::DestinationOut,
            24 => Self::DestinationAtop,
            25 => Self::Xor,
            26 => Self::PlusDarker,
            27 => Self::PlusLighter,
            _ => Self::Normal,
        }
    }
}

/// Premultiplied linear-ish RGBA colour in the destination context's working
/// space, components nominally in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const BLACK: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const WHITE: Self = Self { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub fn clamp01(self) -> Self {
        Self { r: clamp01(self.r), g: clamp01(self.g), b: clamp01(self.b), a: clamp01(self.a) }
    }

    pub fn premultiply(self) -> Self {
        let c = self.clamp01();
        Self { r: c.r * c.a, g: c.g * c.a, b: c.b * c.a, a: c.a }
    }

    pub fn scale(self, s: f64) -> Self {
        Self { r: self.r * s, g: self.g * s, b: self.b * s, a: self.a * s }
    }
}

#[inline]
pub fn clamp01(v: f64) -> f64 {
    if v < 0.0 || v.is_nan() {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

/// Round a normalised `0.0..=1.0` value to `0..=max` with halves rounded up,
/// matching the CoreGraphics spec sheets.
#[inline]
pub fn round_half_up(v: f64, max: f64) -> f64 {
    let x = clamp01(v) * max;
    floor_f64(x + 0.5)
}

#[inline]
pub fn to_u8(v: f64) -> u8 {
    round_half_up(v, 255.0) as u8
}

#[inline]
pub fn to_u16(v: f64) -> u16 {
    round_half_up(v, 65535.0) as u16
}

#[inline]
pub fn floor_f64(x: f64) -> f64 {
    let i = x as i64;
    if (i as f64) > x { (i - 1) as f64 } else { i as f64 }
}

#[inline]
pub fn ceil_f64(x: f64) -> f64 {
    let i = x as i64;
    if (i as f64) < x { (i + 1) as f64 } else { i as f64 }
}

/// Remainder of `x / y` without pulling in `libm`'s `fmod` symbol.
#[inline]
pub fn rem_f64(x: f64, y: f64) -> f64 {
    let q = (x / y) as i64;
    x - (q as f64) * y
}

/// sRGB electro-optical transfer function (IEC 61966-2-1).
fn srgb_to_linear(v: f64) -> f64 {
    if v < 0.0 {
        -srgb_to_linear(-v)
    } else if v <= 0.04045 {
        v / 12.92
    } else {
        pow::pow((v + 0.055) / 1.055, 2.4)
    }
}

/// Inverse sRGB transfer function (linear -> sRGB).
fn linear_to_srgb(v: f64) -> f64 {
    if v < 0.0 {
        -linear_to_srgb(-v)
    } else if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * pow::pow(v, 1.0 / 2.4) - 0.055
    }
}

fn gamma_to_linear(v: f64, g: f64) -> f64 {
    if v < 0.0 { -pow::pow(-v, g) } else { pow::pow(v, g) }
}

fn linear_to_gamma(v: f64, g: f64) -> f64 {
    if v < 0.0 { -pow::pow(-v, 1.0 / g) } else { pow::pow(v, 1.0 / g) }
}

/// 3x3 matrix multiply for RGB/XYZ triplets.
#[inline]
fn mul3(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

// Display P3 <-> linear sRGB (D65 white point, standard matrices from CSS Color 4
// / SMPTE EG 432-1 / IEC 61966-2-1).
const P3_TO_SRGB_LIN: [[f64; 3]; 3] = [
    [1.224_940_176_280_558_8, -0.224_940_176_280_558_8, 0.0],
    [-0.042_056_954_709_688_17, 1.042_056_954_709_688_2, 0.0],
    [-0.019_637_554_590_334_18, -0.078_636_045_550_631_62, 1.098_273_600_140_965_8],
];

const SRGB_TO_P3_LIN: [[f64; 3]; 3] = [
    [0.822_461_968_708_906_6, 0.177_538_031_291_093_4, 0.0],
    [0.033_194_198_850_645_77, 0.966_805_801_149_354_2, 0.0],
    [0.017_082_630_718_224_275, 0.072_397_440_657_366_78, 0.910_519_928_624_409],
];

const BT2020_TO_SRGB_LIN: [[f64; 3]; 3] = [
    [1.660_491_002_108_434_5, -0.587_641_138_788_549_5, -0.072_849_863_319_884_88],
    [-0.124_550_474_521_590_74, 1.132_899_897_125_960_3, -0.008_349_422_604_369_477],
    [-0.018_150_763_354_905_303, -0.100_578_898_008_007_39, 1.118_729_661_362_912_7],
];

const ADOBE_TO_SRGB_LIN: [[f64; 3]; 3] =
    [[1.398_355_7, -0.398_355_7, 0.0], [0.0, 1.0, 0.0], [0.0, -0.042_929, 1.042_929]];

/// Convert a non-premultiplied colour in `src` into linear sRGB `[r, g, b]`.
pub fn to_linear_srgb(src: ColorSpaceKind, comps: &[f64]) -> [f64; 3] {
    match src {
        ColorSpaceKind::DeviceGray | ColorSpaceKind::GenericGrayGamma2_2 => {
            let g = comps.first().copied().unwrap_or(0.0);
            let l = gamma_to_linear(g, 2.2);
            [l, l, l]
        }
        ColorSpaceKind::GenericGray => {
            // Apple Generic Gray uses gamma 1.8.
            let g = comps.first().copied().unwrap_or(0.0);
            let l = gamma_to_linear(g, 1.8);
            [l, l, l]
        }
        ColorSpaceKind::DeviceCmyk | ColorSpaceKind::GenericCmyk => {
            let c = clamp01(comps.first().copied().unwrap_or(0.0));
            let m = clamp01(comps.get(1).copied().unwrap_or(0.0));
            let y = clamp01(comps.get(2).copied().unwrap_or(0.0));
            let k = clamp01(comps.get(3).copied().unwrap_or(0.0));
            let r = (1.0 - c) * (1.0 - k);
            let g = (1.0 - m) * (1.0 - k);
            let b = (1.0 - y) * (1.0 - k);
            [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b)]
        }
        ColorSpaceKind::LinearSRgb | ColorSpaceKind::ExtendedLinearSRgb => [
            comps.first().copied().unwrap_or(0.0),
            comps.get(1).copied().unwrap_or(0.0),
            comps.get(2).copied().unwrap_or(0.0),
        ],
        ColorSpaceKind::GenericRgbLinear => [
            comps.first().copied().unwrap_or(0.0),
            comps.get(1).copied().unwrap_or(0.0),
            comps.get(2).copied().unwrap_or(0.0),
        ],
        ColorSpaceKind::ExtendedLinearItur2020 => {
            let v = [
                comps.first().copied().unwrap_or(0.0),
                comps.get(1).copied().unwrap_or(0.0),
                comps.get(2).copied().unwrap_or(0.0),
            ];
            mul3(BT2020_TO_SRGB_LIN, v)
        }
        ColorSpaceKind::DisplayP3 => {
            let v = [
                srgb_to_linear(comps.first().copied().unwrap_or(0.0)),
                srgb_to_linear(comps.get(1).copied().unwrap_or(0.0)),
                srgb_to_linear(comps.get(2).copied().unwrap_or(0.0)),
            ];
            mul3(P3_TO_SRGB_LIN, v)
        }
        ColorSpaceKind::GenericRgb => {
            // Apple Generic RGB uses gamma 1.8.
            [
                gamma_to_linear(comps.first().copied().unwrap_or(0.0), 1.8),
                gamma_to_linear(comps.get(1).copied().unwrap_or(0.0), 1.8),
                gamma_to_linear(comps.get(2).copied().unwrap_or(0.0), 1.8),
            ]
        }
        ColorSpaceKind::AdobeRgb1998 => {
            let v = [
                gamma_to_linear(comps.first().copied().unwrap_or(0.0), 2.199_218_75),
                gamma_to_linear(comps.get(1).copied().unwrap_or(0.0), 2.199_218_75),
                gamma_to_linear(comps.get(2).copied().unwrap_or(0.0), 2.199_218_75),
            ];
            mul3(ADOBE_TO_SRGB_LIN, v)
        }
        ColorSpaceKind::DeviceRgb
        | ColorSpaceKind::SRgb
        | ColorSpaceKind::ExtendedSRgb
        | ColorSpaceKind::Itur2100Pq
        | ColorSpaceKind::Itur2100Hlg => [
            srgb_to_linear(comps.first().copied().unwrap_or(0.0)),
            srgb_to_linear(comps.get(1).copied().unwrap_or(0.0)),
            srgb_to_linear(comps.get(2).copied().unwrap_or(0.0)),
        ],
    }
}

/// Convert linear sRGB `[r, g, b]` into `dst` (excluding alpha).
pub fn from_linear_srgb(dst: ColorSpaceKind, lin: [f64; 3], out: &mut [f64]) {
    match dst {
        ColorSpaceKind::DeviceGray | ColorSpaceKind::GenericGrayGamma2_2 => {
            let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
            if let Some(o) = out.first_mut() {
                *o = clamp01(linear_to_gamma(y, 2.2));
            }
        }
        ColorSpaceKind::GenericGray => {
            let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
            if let Some(o) = out.first_mut() {
                *o = clamp01(linear_to_gamma(y, 1.8));
            }
        }
        ColorSpaceKind::DeviceCmyk | ColorSpaceKind::GenericCmyk => {
            let r = clamp01(linear_to_srgb(lin[0]));
            let g = clamp01(linear_to_srgb(lin[1]));
            let b = clamp01(linear_to_srgb(lin[2]));
            let k = 1.0 - r.max(g).max(b);
            let denom = 1.0 - k;
            let (c, m, y) = if denom <= 1e-12 {
                (0.0, 0.0, 0.0)
            } else {
                ((1.0 - r - k) / denom, (1.0 - g - k) / denom, (1.0 - b - k) / denom)
            };
            if out.len() >= 4 {
                out[0] = clamp01(c);
                out[1] = clamp01(m);
                out[2] = clamp01(y);
                out[3] = clamp01(k);
            }
        }
        ColorSpaceKind::DisplayP3 => {
            let p3 = mul3(SRGB_TO_P3_LIN, lin);
            if out.len() >= 3 {
                out[0] = clamp01(linear_to_srgb(p3[0]));
                out[1] = clamp01(linear_to_srgb(p3[1]));
                out[2] = clamp01(linear_to_srgb(p3[2]));
            }
        }
        ColorSpaceKind::LinearSRgb => {
            if out.len() >= 3 {
                out[0] = clamp01(lin[0]);
                out[1] = clamp01(lin[1]);
                out[2] = clamp01(lin[2]);
            }
        }
        ColorSpaceKind::ExtendedLinearSRgb | ColorSpaceKind::GenericRgbLinear => {
            if out.len() >= 3 {
                out[0] = lin[0];
                out[1] = lin[1];
                out[2] = lin[2];
            }
        }
        ColorSpaceKind::ExtendedSRgb => {
            if out.len() >= 3 {
                out[0] = linear_to_srgb(lin[0]);
                out[1] = linear_to_srgb(lin[1]);
                out[2] = linear_to_srgb(lin[2]);
            }
        }
        ColorSpaceKind::GenericRgb => {
            if out.len() >= 3 {
                out[0] = clamp01(linear_to_gamma(lin[0], 1.8));
                out[1] = clamp01(linear_to_gamma(lin[1], 1.8));
                out[2] = clamp01(linear_to_gamma(lin[2], 1.8));
            }
        }
        _ => {
            if out.len() >= 3 {
                out[0] = clamp01(linear_to_srgb(lin[0]));
                out[1] = clamp01(linear_to_srgb(lin[1]));
                out[2] = clamp01(linear_to_srgb(lin[2]));
            }
        }
    }
}

/// Convert colour components (including trailing alpha) from `src` to `dst`
/// non-premultiplied `Rgba` in `dst`'s encoded RGB space.
pub fn convert_components(src: ColorSpaceKind, dst: ColorSpaceKind, comps: &[f64]) -> Rgba {
    let n = src.components();
    let alpha = comps.get(n).copied().unwrap_or(1.0);
    if src == dst {
        return match src.model() {
            ColorSpaceModel::Monochrome => {
                let g = comps.first().copied().unwrap_or(0.0);
                Rgba::new(g, g, g, alpha)
            }
            ColorSpaceModel::Cmyk => {
                let c = clamp01(comps.first().copied().unwrap_or(0.0));
                let m = clamp01(comps.get(1).copied().unwrap_or(0.0));
                let y = clamp01(comps.get(2).copied().unwrap_or(0.0));
                let k = clamp01(comps.get(3).copied().unwrap_or(0.0));
                Rgba::new((1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k), alpha)
            }
            _ => Rgba::new(
                comps.first().copied().unwrap_or(0.0),
                comps.get(1).copied().unwrap_or(0.0),
                comps.get(2).copied().unwrap_or(0.0),
                alpha,
            ),
        };
    }
    // Same-curve device/sRGB passthrough avoids unnecessary round-trip drift.
    if matches!(
        (src, dst),
        (ColorSpaceKind::DeviceRgb, ColorSpaceKind::SRgb) | (ColorSpaceKind::SRgb, ColorSpaceKind::DeviceRgb)
    ) {
        return Rgba::new(
            comps.first().copied().unwrap_or(0.0),
            comps.get(1).copied().unwrap_or(0.0),
            comps.get(2).copied().unwrap_or(0.0),
            alpha,
        );
    }
    if matches!((src, dst), (ColorSpaceKind::DeviceGray, ColorSpaceKind::GenericGrayGamma2_2)) {
        let g = comps.first().copied().unwrap_or(0.0);
        return Rgba::new(g, g, g, alpha);
    }
    let lin = to_linear_srgb(src, comps);
    let mut rgb = [0.0; 3];
    from_linear_srgb(
        if matches!(dst.model(), ColorSpaceModel::Rgb) { dst } else { ColorSpaceKind::SRgb },
        lin,
        &mut rgb,
    );
    Rgba::new(rgb[0], rgb[1], rgb[2], alpha)
}

/// Convert an sRGB-encoded RGB triplet to grayscale using Rec. 709 luminance.
#[inline]
pub fn rgb_to_gray(r: f64, g: f64, b: f64) -> f64 {
    let lr = srgb_to_linear(clamp01(r));
    let lg = srgb_to_linear(clamp01(g));
    let lb = srgb_to_linear(clamp01(b));
    let y = 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
    clamp01(linear_to_srgb(y))
}

/// Composite premultiplied `src` over premultiplied `dst` using `mode`.
pub fn blend(src: Rgba, dst: Rgba, mode: BlendMode) -> Rgba {
    let sa = clamp01(src.a);
    let da = clamp01(dst.a);
    match mode {
        BlendMode::Clear => Rgba::TRANSPARENT,
        BlendMode::Copy => src,
        BlendMode::SourceIn => dst_scale(src, da),
        BlendMode::SourceOut => dst_scale(src, 1.0 - da),
        BlendMode::SourceAtop => Rgba::new(
            src.r * da + dst.r * (1.0 - sa),
            src.g * da + dst.g * (1.0 - sa),
            src.b * da + dst.b * (1.0 - sa),
            sa * da + da * (1.0 - sa),
        ),
        BlendMode::DestinationOver => Rgba::new(
            dst.r + src.r * (1.0 - da),
            dst.g + src.g * (1.0 - da),
            dst.b + src.b * (1.0 - da),
            da + sa * (1.0 - da),
        ),
        BlendMode::DestinationIn => dst_scale(dst, sa),
        BlendMode::DestinationOut => dst_scale(dst, 1.0 - sa),
        BlendMode::DestinationAtop => Rgba::new(
            dst.r * sa + src.r * (1.0 - da),
            dst.g * sa + src.g * (1.0 - da),
            dst.b * sa + src.b * (1.0 - da),
            da * sa + sa * (1.0 - da),
        ),
        BlendMode::Xor => Rgba::new(
            src.r * (1.0 - da) + dst.r * (1.0 - sa),
            src.g * (1.0 - da) + dst.g * (1.0 - sa),
            src.b * (1.0 - da) + dst.b * (1.0 - sa),
            sa * (1.0 - da) + da * (1.0 - sa),
        ),
        BlendMode::PlusDarker => Rgba::new(
            clamp01(1.0 - ((1.0 - src.r) + (1.0 - dst.r))),
            clamp01(1.0 - ((1.0 - src.g) + (1.0 - dst.g))),
            clamp01(1.0 - ((1.0 - src.b) + (1.0 - dst.b))),
            clamp01(sa + da),
        ),
        BlendMode::PlusLighter => {
            Rgba::new(clamp01(src.r + dst.r), clamp01(src.g + dst.g), clamp01(src.b + dst.b), clamp01(sa + da))
        }
        BlendMode::Normal => Rgba::new(
            src.r + dst.r * (1.0 - sa),
            src.g + dst.g * (1.0 - sa),
            src.b + dst.b * (1.0 - sa),
            sa + da * (1.0 - sa),
        ),
        _ => blend_separable_or_nonsep(src, dst, mode),
    }
}

#[inline]
fn dst_scale(c: Rgba, s: f64) -> Rgba {
    Rgba::new(c.r * s, c.g * s, c.b * s, c.a * s)
}

fn unpremul(c: Rgba) -> [f64; 3] {
    if c.a <= 1e-12 { [0.0; 3] } else { [clamp01(c.r / c.a), clamp01(c.g / c.a), clamp01(c.b / c.a)] }
}

fn lum(c: [f64; 3]) -> f64 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(mut c: [f64; 3]) -> [f64; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0.0 && l != n {
        for ch in &mut c {
            *ch = l + ((*ch - l) * l) / (l - n);
        }
    }
    if x > 1.0 && x != l {
        for ch in &mut c {
            *ch = l + ((*ch - l) * (1.0 - l)) / (x - l);
        }
    }
    c
}

fn set_lum(c: [f64; 3], l: f64) -> [f64; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: [f64; 3]) -> f64 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f64; 3], s: f64) -> [f64; 3] {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let mut out = [0.0; 3];
    if c[idx[2]] > c[idx[0]] {
        out[idx[1]] = (c[idx[1]] - c[idx[0]]) * s / (c[idx[2]] - c[idx[0]]);
        out[idx[2]] = s;
    }
    out
}

fn blend_channel(sc: f64, dc: f64, mode: BlendMode) -> f64 {
    match mode {
        BlendMode::Multiply => sc * dc,
        BlendMode::Screen => sc + dc - sc * dc,
        BlendMode::Overlay => blend_channel(dc, sc, BlendMode::HardLight),
        BlendMode::Darken => sc.min(dc),
        BlendMode::Lighten => sc.max(dc),
        BlendMode::ColorDodge => {
            if dc <= 0.0 {
                0.0
            } else if sc >= 1.0 {
                1.0
            } else {
                1.0f64.min(dc / (1.0 - sc))
            }
        }
        BlendMode::ColorBurn => {
            if dc >= 1.0 {
                1.0
            } else if sc <= 0.0 {
                0.0
            } else {
                1.0 - 1.0f64.min((1.0 - dc) / sc)
            }
        }
        BlendMode::HardLight => {
            if sc <= 0.5 {
                2.0 * sc * dc
            } else {
                let s2 = 2.0 * sc - 1.0;
                s2 + dc - s2 * dc
            }
        }
        BlendMode::SoftLight => {
            if sc <= 0.5 {
                dc - (1.0 - 2.0 * sc) * dc * (1.0 - dc)
            } else {
                let d = if dc <= 0.25 { ((16.0 * dc - 12.0) * dc + 4.0) * dc } else { poly_libm::roots::sqrt(dc) };
                dc + (2.0 * sc - 1.0) * (d - dc)
            }
        }
        BlendMode::Difference => (sc - dc).abs(),
        BlendMode::Exclusion => sc + dc - 2.0 * sc * dc,
        _ => sc,
    }
}

fn blend_separable_or_nonsep(src: Rgba, dst: Rgba, mode: BlendMode) -> Rgba {
    let sa = clamp01(src.a);
    let da = clamp01(dst.a);
    let cs = unpremul(src);
    let cd = unpremul(dst);
    let blended = match mode {
        BlendMode::Hue => set_lum(set_sat(cs, sat(cd)), lum(cd)),
        BlendMode::Saturation => set_lum(set_sat(cd, sat(cs)), lum(cd)),
        BlendMode::Color => set_lum(cs, lum(cd)),
        BlendMode::Luminosity => set_lum(cd, lum(cs)),
        _ => [blend_channel(cs[0], cd[0], mode), blend_channel(cs[1], cd[1], mode), blend_channel(cs[2], cd[2], mode)],
    };
    let out_a = sa + da * (1.0 - sa);
    let out_r = (1.0 - da) * src.r + (1.0 - sa) * dst.r + sa * da * blended[0];
    let out_g = (1.0 - da) * src.g + (1.0 - sa) * dst.g + sa * da * blended[1];
    let out_b = (1.0 - da) * src.b + (1.0 - sa) * dst.b + sa * da * blended[2];
    Rgba::new(out_r, out_g, out_b, out_a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorspace_conversions_match_spec() {
        // sRGB (0.2, 0.4, 0.6) -> Display P3 ~ (0.24987, 0.39523, 0.58404)
        let lin = to_linear_srgb(ColorSpaceKind::SRgb, &[0.2, 0.4, 0.6]);
        let mut p3 = [0.0; 3];
        from_linear_srgb(ColorSpaceKind::DisplayP3, lin, &mut p3);
        assert!((p3[0] - 0.24987).abs() < 0.002, "p3[0]={}", p3[0]);
        assert!((p3[1] - 0.39523).abs() < 0.002, "p3[1]={}", p3[1]);
        assert!((p3[2] - 0.58404).abs() < 0.002, "p3[2]={}", p3[2]);

        // Display P3 (0.2, 0.4, 0.6) -> sRGB bytes 1b 68 9d
        let c_p3 = convert_components(ColorSpaceKind::DisplayP3, ColorSpaceKind::SRgb, &[0.2, 0.4, 0.6, 1.0]);
        assert!((to_u8(c_p3.r) as i16 - 0x1b).abs() <= 1);
        assert!((to_u8(c_p3.g) as i16 - 0x68).abs() <= 1);
        assert!((to_u8(c_p3.b) as i16 - 0x9d).abs() <= 1);

        // LinearSRGB (0.2, 0.4, 0.6) -> sRGB bytes 7c aa cb
        let c_lin = convert_components(ColorSpaceKind::LinearSRgb, ColorSpaceKind::SRgb, &[0.2, 0.4, 0.6, 1.0]);
        assert_eq!((to_u8(c_lin.r), to_u8(c_lin.g), to_u8(c_lin.b)), (0x7c, 0xaa, 0xcb));

        // Extended sRGB out-of-gamut clamped.
        let c_ext = convert_components(ColorSpaceKind::ExtendedSRgb, ColorSpaceKind::SRgb, &[1.2, -0.1, 0.5, 1.0]);
        assert_eq!((to_u8(c_ext.r), to_u8(c_ext.g), to_u8(c_ext.b)), (0xff, 0x00, 0x80));
    }

    #[test]
    fn blend_modes_match_spec() {
        let s = Rgba::new(0.3, 0.6, 0.9, 1.0);
        let d = Rgba::new(0.8, 0.4, 0.2, 1.0);

        let norm = blend(s, d, BlendMode::Normal);
        assert_eq!((to_u8(norm.r), to_u8(norm.g), to_u8(norm.b), to_u8(norm.a)), (0x4d, 0x99, 0xe6, 0xff));

        let mul = blend(s, d, BlendMode::Multiply);
        // Float multiply: 0.3 * 0.8 * 255 = 61.2 -> 61 (0x3d); macOS's 8-bit
        // path gives 0x3e (62).
        assert!((to_u8(mul.r) as i16 - 0x3e).abs() <= 1);
        assert_eq!((to_u8(mul.g), to_u8(mul.b), to_u8(mul.a)), (0x3d, 0x2e, 0xff));

        let scr = blend(s, d, BlendMode::Screen);
        assert_eq!((to_u8(scr.r), to_u8(scr.g), to_u8(scr.b), to_u8(scr.a)), (0xdb, 0xc2, 0xeb, 0xff));

        let dark = blend(s, d, BlendMode::Darken);
        assert_eq!((to_u8(dark.r), to_u8(dark.g), to_u8(dark.b), to_u8(dark.a)), (0x4d, 0x66, 0x33, 0xff));

        let light = blend(s, d, BlendMode::Lighten);
        assert_eq!((to_u8(light.r), to_u8(light.g), to_u8(light.b), to_u8(light.a)), (0xcc, 0x99, 0xe6, 0xff));

        let half_s = Rgba::new(0.3, 0.6, 0.9, 0.5).premultiply();
        let half_over_d = blend(half_s, d, BlendMode::Normal);
        assert_eq!(
            (to_u8(half_over_d.r), to_u8(half_over_d.g), to_u8(half_over_d.b), to_u8(half_over_d.a)),
            (0x8c, 0x80, 0x8c, 0xff)
        );
    }
}
