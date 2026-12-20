//! Direct2D brushes (`SolidColorBrush`, `LinearGradientBrush`,
//! `RadialGradientBrush`, `BitmapBrush`) and gradient stop sampling.

use alloc::vec::Vec;

use crate::bitmap::{Bitmap, InterpolationMode};
use crate::math::{ColorF, Matrix3x2F, Point2F, clamp01, floor_f32, sqrt_f32};

/// `D2D1_EXTEND_MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtendMode {
    Clamp = 0,
    Wrap = 1,
    Mirror = 2,
}

impl ExtendMode {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Wrap,
            2 => Self::Mirror,
            _ => Self::Clamp,
        }
    }

    pub fn apply(self, t: f32) -> f32 {
        match self {
            Self::Clamp => clamp01(t),
            Self::Wrap => {
                let f = t - floor_f32(t);
                clamp01(f)
            }
            Self::Mirror => {
                let p = t - 2.0 * floor_f32(t * 0.5);
                let m = if p > 1.0 { 2.0 - p } else { p };
                clamp01(m)
            }
        }
    }
}

/// `D2D1_GRADIENT_STOP`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    pub position: f32,
    pub color: ColorF,
}

/// Sorted gradient stop list.
#[derive(Clone, Debug)]
pub struct GradientStops {
    pub stops: Vec<GradientStop>,
    pub extend_mode: ExtendMode,
}

impl GradientStops {
    pub fn new(mut stops: Vec<GradientStop>, extend_mode: ExtendMode) -> Self {
        stops.sort_by(|a, b| a.position.partial_cmp(&b.position).unwrap_or(core::cmp::Ordering::Equal));
        Self { stops, extend_mode }
    }

    pub fn sample(&self, t: f32) -> ColorF {
        if self.stops.is_empty() {
            return ColorF::TRANSPARENT;
        }
        let u = self.extend_mode.apply(t);
        if u <= self.stops[0].position {
            return self.stops[0].color.clamped();
        }
        let last = self.stops.last().unwrap();
        if u >= last.position {
            return last.color.clamped();
        }
        for w in self.stops.windows(2) {
            let (a, b) = (w[0], w[1]);
            if u >= a.position && u <= b.position {
                let span = b.position - a.position;
                let k = if span <= 1e-6 { 0.0 } else { (u - a.position) / span };
                return a.color.lerp(b.color, k).clamped();
            }
        }
        last.color.clamped()
    }
}

/// A resolved brush ready for pixel sampling in device coordinates.
#[derive(Clone, Debug)]
pub enum Brush {
    Solid {
        color: ColorF,
        opacity: f32,
    },
    LinearGradient {
        start: Point2F,
        end: Point2F,
        stops: GradientStops,
        opacity: f32,
        /// Combined brush-to-device inverse transform.
        inv_transform: Matrix3x2F,
    },
    RadialGradient {
        center: Point2F,
        offset: Point2F,
        radius_x: f32,
        radius_y: f32,
        stops: GradientStops,
        opacity: f32,
        inv_transform: Matrix3x2F,
    },
    Bitmap {
        bitmap: Bitmap,
        extend_x: ExtendMode,
        extend_y: ExtendMode,
        interpolation: InterpolationMode,
        opacity: f32,
        inv_transform: Matrix3x2F,
    },
}

impl Brush {
    pub fn solid(color: ColorF, opacity: f32) -> Self {
        Self::Solid { color, opacity: clamp01(opacity) }
    }

    /// Sample the brush at device-space pixel `(x, y)`, returning premultiplied
    /// RGBA floats `[r, g, b, a]`.
    pub fn sample_premul(&self, x: f32, y: f32) -> [f32; 4] {
        match self {
            Self::Solid { color, opacity } => {
                let c = color.with_opacity(*opacity);
                [c.r * c.a, c.g * c.a, c.b * c.a, c.a]
            }
            Self::LinearGradient { start, end, stops, opacity, inv_transform } => {
                let p = inv_transform.transform_point(Point2F::new(x, y));
                let dx = end.x - start.x;
                let dy = end.y - start.y;
                let len_sq = dx * dx + dy * dy;
                let t = if len_sq <= 1e-10 { 0.0 } else { ((p.x - start.x) * dx + (p.y - start.y) * dy) / len_sq };
                let c = stops.sample(t).with_opacity(*opacity);
                [c.r * c.a, c.g * c.a, c.b * c.a, c.a]
            }
            Self::RadialGradient { center, offset, radius_x, radius_y, stops, opacity, inv_transform } => {
                let p = inv_transform.transform_point(Point2F::new(x, y));
                let rx = radius_x.abs().max(1e-6);
                let ry = radius_y.abs().max(1e-6);
                let ox = center.x + offset.x;
                let oy = center.y + offset.y;
                let nx = (p.x - ox) / rx;
                let ny = (p.y - oy) / ry;
                let t = sqrt_f32(nx * nx + ny * ny);
                let c = stops.sample(t).with_opacity(*opacity);
                [c.r * c.a, c.g * c.a, c.b * c.a, c.a]
            }
            Self::Bitmap { bitmap, extend_x, extend_y, interpolation, opacity, inv_transform } => {
                let p = inv_transform.transform_point(Point2F::new(x, y));
                if bitmap.width == 0 || bitmap.height == 0 {
                    return [0.0; 4];
                }
                let u = extend_x.apply(p.x / bitmap.width as f32) * (bitmap.width - 1) as f32;
                let v = extend_y.apply(p.y / bitmap.height as f32) * (bitmap.height - 1) as f32;
                let mut px = bitmap.sample_premul(u, v, *interpolation);
                let op = clamp01(*opacity);
                for ch in &mut px {
                    *ch *= op;
                }
                px
            }
        }
    }

    pub fn as_solid_color(&self) -> Option<ColorF> {
        match self {
            Self::Solid { color, opacity } => Some(color.with_opacity(*opacity)),
            _ => None,
        }
    }
}
