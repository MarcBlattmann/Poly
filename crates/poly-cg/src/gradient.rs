//! Colour gradients (`<CoreGraphics/CGGradient.h>`): linear and radial
//! interpolation across stops in the gradient's colour space, converted to the
//! destination context's colour space on demand.

use crate::color::{ColorSpaceKind, Rgba, convert_components};
use alloc::vec::Vec;

/// `kCGGradientDrawsBeforeStartLocation`.
pub const DRAWS_BEFORE_START: u32 = 1 << 0;

/// `kCGGradientDrawsAfterEndLocation`.
pub const DRAWS_AFTER_END: u32 = 1 << 1;

/// One gradient colour stop with components in the gradient's colour space
/// (including trailing alpha).
#[derive(Clone, Debug, PartialEq)]
pub struct GradientStop {
    pub location: f64,
    pub components: Vec<f64>,
}

/// A `CGGradient`.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub space: ColorSpaceKind,
    pub stops: Vec<GradientStop>,
}

impl Gradient {
    /// Build a gradient from raw component array and optional location array.
    /// Returns `None` if `count == 0` or `components` is too short.
    pub fn from_components(
        space: ColorSpaceKind,
        components: &[f64],
        locations: Option<&[f64]>,
        count: usize,
    ) -> Option<Self> {
        if count == 0 {
            return None;
        }
        let stride = space.components() + 1;
        if components.len() < count.checked_mul(stride)? {
            return None;
        }
        if let Some(locs) = locations
            && locs.len() < count
        {
            return None;
        }
        let mut stops = Vec::with_capacity(count);
        for i in 0..count {
            let loc = match locations {
                Some(locs) => locs[i],
                None if count == 1 => 0.0,
                None => i as f64 / (count - 1) as f64,
            };
            stops.push(GradientStop { location: loc, components: components[i * stride..(i + 1) * stride].to_vec() });
        }
        stops.sort_by(|a, b| a.location.total_cmp(&b.location));
        Some(Self { space, stops })
    }

    /// Sample the gradient at parameter `t` in `0.0..=1.0`, returning a
    /// premultiplied colour in `dst_space`.
    pub fn sample(&self, t: f64, dst_space: ColorSpaceKind) -> Rgba {
        let n = self.stops.len();
        if n == 0 {
            return Rgba::TRANSPARENT;
        }
        if n == 1 || t <= self.stops[0].location {
            return convert_components(self.space, dst_space, &self.stops[0].components).premultiply();
        }
        if t >= self.stops[n - 1].location {
            return convert_components(self.space, dst_space, &self.stops[n - 1].components).premultiply();
        }
        for i in 0..n - 1 {
            let a = &self.stops[i];
            let b = &self.stops[i + 1];
            if t >= a.location && t <= b.location {
                let span = b.location - a.location;
                let u = if span <= 1e-12 { 0.0 } else { (t - a.location) / span };
                let mut interp = Vec::with_capacity(a.components.len());
                for (&va, &vb) in a.components.iter().zip(b.components.iter()) {
                    interp.push(va + (vb - va) * u);
                }
                return convert_components(self.space, dst_space, &interp).premultiply();
            }
        }
        convert_components(self.space, dst_space, &self.stops[n - 1].components).premultiply()
    }
}
